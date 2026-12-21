# API for other programs

Other programs can use ChatTower like an OpenAI model: anything that speaks
OpenAI's chat completions, such as LibreChat, editor plugins, scripts or the
`openai` libraries. They get the models that the user may use, and the user's
projects as models of their own. Each reply goes the same way as one in the web
chat, so tools, knowledge bases, memory, project instructions and files, and
token limits all apply.

## Turning it on

The API is off until an admin turns it on in **Administration → API**. Then
every user can make keys for it in **Settings → API**. A key is shown once, when
it is made; ChatTower keeps only a hash of it. Make one key for each program, so
you can revoke one without the others. A user can have 20 keys. Admins see
everyone's keys in **Administration → API** and can revoke any of them.

A key can do what its user can: the same models, the same permissions, and the
same monthly token limit. Keys of a user who can't sign in any more stop
working, and turning the API off stops all of them.

Send the key in the `Authorization` header:

```sh
curl https://chat.example.com/v1/models -H "Authorization: Bearer ct-…"
```

Behind nginx, `/v1/` has to reach the app like `/api/` does: see
[nginx.md](nginx.md).

## Models

`GET /v1/models` lists the models of every server the user may use, and the
user's projects:

```json
{"object":"list","data":[
  {"id":"1/gpt-4o","object":"model","created":0,"owned_by":"OpenAI"},
  {"id":"2/qwen3-32b","object":"model","created":0,"owned_by":"Home server"},
  {"id":"project:7-trip-to-rome","object":"model","created":0,"owned_by":"project"}
]}
```

A model id is one of these:

| Id | Means |
|---|---|
| `1/gpt-4o` | model `gpt-4o` on server 1. Everything after the first `/` is the model's name, so `2/meta/llama-3` works too. |
| `1` | the default model of server 1 |
| `gpt-4o` | the server whose default model this is, or else the only server the user may use |
| `project:7` | project 7: its instructions, files, knowledge bases and memory, with its model. What comes after `project:7-` is only its name for people. |

Like in the web chat, a model name that the server doesn't have any more falls
back to its default model. A server or project that the user may not use
answers `404` with the code `model_not_found`.

## Chat completions

`POST /v1/chat/completions` takes OpenAI's format:

```sh
curl https://chat.example.com/v1/chat/completions \
  -H "Authorization: Bearer ct-…" \
  -H "Content-Type: application/json" \
  -d '{"model": "1/gpt-4o", "messages": [
        {"role": "system", "content": "Answer in one sentence."},
        {"role": "user", "content": "Why is the sky blue?"}]}'
```

```json
{"id":"chatcmpl-812","object":"chat.completion","created":1798761600,"model":"1/gpt-4o",
 "choices":[{"index":0,"message":{"role":"assistant","content":"Air scatters blue light more than red light."},"finish_reason":"stop"}],
 "usage":{"prompt_tokens":1520,"completion_tokens":12,"total_tokens":1532}}
```

With `"stream": true`, the answer comes word by word as server-sent events, and
ends with `data: [DONE]`. `"stream_options": {"include_usage": true}` adds a
last chunk with the tokens:

```sh
curl -N https://chat.example.com/v1/chat/completions \
  -H "Authorization: Bearer ct-…" \
  -H "Content-Type: application/json" \
  -d '{"model": "project:7", "stream": true, "stream_options": {"include_usage": true},
       "messages": [{"role": "user", "content": "Plan the first day."}]}'
```

```text
data: {"id":"chatcmpl-813","object":"chat.completion.chunk","created":1798761600,"model":"project:7","choices":[{"index":0,"delta":{"role":"assistant","content":"Start"},"finish_reason":null}]}

data: {"id":"chatcmpl-813","object":"chat.completion.chunk","created":1798761600,"model":"project:7","choices":[{"index":0,"delta":{"content":" at the Colosseum"},"finish_reason":null}]}

data: {"id":"chatcmpl-813","object":"chat.completion.chunk","created":1798761600,"model":"project:7","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}

data: {"id":"chatcmpl-813","object":"chat.completion.chunk","created":1798761600,"model":"project:7","choices":[],"usage":{"prompt_tokens":2310,"completion_tokens":148,"total_tokens":2458}}

data: [DONE]
```

What the model thinks comes as `reasoning_content` in the deltas, as with
other servers that show it. While a tool runs, nothing comes but a
`: ping` comment every 15 seconds; text after a tool begins with an empty line.

### What a request can have

| Field | |
|---|---|
| `model` | see [Models](#models) |
| `messages` | `system`, `developer`, `user` and `assistant` messages, with text or a list of text parts. The last one has to be from the user. System and developer messages are added to ChatTower's own instructions. |
| `stream`, `stream_options.include_usage` | as above |
| `reasoning_effort` | `none`, `minimal`, `low`, `medium`, `high` or `xhigh`, for models that can think |
| `store` | `true` keeps the conversation as a chat in the user's list |

Other fields, like `temperature`, `max_tokens` or `tools`, are ignored: the
model gets ChatTower's settings and tools. Pictures and files in messages, and
`tool` messages, are refused with `400`. A request can be at most 120 KB.

### Chats

A request without `"store": true` leaves nothing behind. ChatTower writes it
into a hidden chat, like a temporary one, and deletes that when the answer is
sent; if ChatTower was stopped in between, within a day. When the program
disconnects, the reply stops. The model still knows the user's memory, and can
add to it, like in a normal chat.

With `"store": true`, the conversation stays in the user's list, and the user
can open it in the browser, even while the answer is still being written. The
reply goes on when the program disconnects, like when a browser tab closes.

### Tools that ask first

Some tools ask the user before they run. Nobody can answer that here, so the
model hears that the call was not allowed, and goes on without it.

## When it is busy

Requests wait in line like replies in the web chat. When even the line is full,
the answer is `429` with `Retry-After: 5`; OpenAI's libraries then try again by
themselves.

A streaming request that waits gets its head and then a ping every 15 seconds.
A request without streaming that takes longer than 15 seconds gets its head
early too, and then a space every 15 seconds, so that proxies don't give up.
Spaces before JSON are allowed, so programs read the answer as usual. An error
after that comes in the body, with status 200.

## Errors

Errors look like OpenAI's:

```json
{"error":{"message":"This API key is wrong or was revoked.","type":"authentication_error","code":"wrong_key"}}
```

| Status | Code | |
|---|---|---|
| 401 | `no_key`, `wrong_key` | no key, or one that doesn't work |
| 403 | `api_off` | the admin has turned the API off |
| 404 | `model_not_found` | no such model, or not for this user |
| 400 | `no_question`, `bad_role`, `only_text`, `bad_json` | the request doesn't fit |
| 415 | `json_only` | the body isn't sent as `application/json` |
| 413 | `too_large` | more than 120 KB |
| 429 | `token_limit` | the user's tokens for this month are used up |
| 429 | `busy` | the line is full; try again |
| 502 | `server_…`, `llm_…` | the model's server failed |

While streaming, an error comes as an event with the same `error` object,
followed by `data: [DONE]`.

## Examples

With OpenAI's Python library:

```python
from openai import OpenAI

client = OpenAI(base_url="https://chat.example.com/v1", api_key="ct-…")
reply = client.chat.completions.create(model="1/gpt-4o", messages=[{"role": "user", "content": "Hello"}])
print(reply.choices[0].message.content)
```

As a custom endpoint in LibreChat's `librechat.yaml`:

```yaml
endpoints:
  custom:
    - name: "ChatTower"
      apiKey: "ct-…"
      baseURL: "https://chat.example.com/v1"
      models:
        default: ["1/gpt-4o"]
        fetch: true
```
