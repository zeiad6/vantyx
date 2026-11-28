# Multimodal request validation

Status: implemented and verified offline on 2026-11-28 (T-136). No live
multimodal backend has been verified.

## Scope

`ChatRequest::validate` is the provider-neutral gate that runs before any chat
transport. It validates message roles, tool-result linkage, and media content
parts so that a malformed or oversized request fails locally with a stable
error instead of reaching a provider. It is a shape and resource guard, not an
image or audio pipeline:

- It does not fetch `http(s)` URLs.
- It does not decode base64 payloads.
- It does not resize, transcode, or inspect media.
- It does not prove that a specific model accepts a modality.

Provider capability checks still run after validation. A malformed request is
`AI_E_INVALID_REQUEST`; a capability mismatch is `AI_E_UNSUPPORTED`.

## Limits

| Item | Limit |
| --- | --- |
| Messages per request | 2,048 |
| Content parts per message | 64 |
| Text part | 1 Mi characters |
| Tool-call argument string | 1 Mi characters |
| Media URL | 8 Mi characters |
| Total content per request | 16 Mi characters |

Character counts are Unicode scalar values, not bytes. The total includes text
parts, media URLs, and tool-call ids, names, and arguments.

## Message rules

- Tool calls appear only on assistant messages.
- A tool result has a non-empty `tool_call_id`, no tool calls, and text-only
  content.
- Tool-call ids and names are non-empty and unique within one assistant message.
- Tool-call arguments are not parsed here. The agent parses them before
  execution and feeds a JSON error back to the model, so invalid arguments must
  remain representable in history.

## Media rules

Accepted URL forms:

```text
https://host/path
http://host/path
data:<media-type>;base64,<payload>
```

- `file:`, `ftp:`, relative paths, and any other scheme are rejected.
- URLs may not contain whitespace or ASCII control characters.
- An `http(s)` URL must include a non-empty authority.
- A data URL must use the `;base64` marker and a non-empty base64 payload
  (`A–Z`, `a–z`, `0–9`, `+`, `/`, `=`). Percent-encoded data URLs are rejected.
- The media type must match the content-part kind:

| Kind | Accepted media types |
| --- | --- |
| Image | `image/png`, `image/jpeg`, `image/webp`, `image/gif` |
| Audio | `audio/wav`, `audio/x-wav`, `audio/wave`, `audio/mpeg`, `audio/mp3`, `audio/ogg`, `audio/webm` |
| Video | `video/mp4`, `video/webm`, `video/ogg` |

- Image `detail`, when present, is `auto`, `low`, or `high`.
- Validation errors never echo the URL, because a signed URL can contain a
  credential. They name the message index, the kind, and the violated rule.

## Capability behavior

The OpenAI-compatible adapter maps the validated request to provider JSON:

- Image parts require `vision`.
- Audio parts require `audio_input`.
- Video parts are always rejected.
- The mock provider advertises no vision or audio input.

`ProviderCapabilities::openai_compatible` enables vision because the adapter can
express image parts, but actual model support is model-dependent. Audio is
disabled unless a caller enables it explicitly. No shipped CLI path sends audio
or video.

## What this does not claim

- No provider has been exercised with a real image, audio, or video request.
- The OpenAI-compatible audio mapping is not validated against a live endpoint.
- There is no MIME sniffing, malware scanning, content moderation, token
  accounting for media, or per-model modality discovery.
- URL allowlisting does not prevent a provider from fetching an internal
  `http://` address; that is the provider's network boundary, not Vantyx's.

## Tests

Offline unit tests in `src/ai/provider.rs` cover:

- a valid base64 PNG data URL and a valid HTTPS image URL;
- invalid image `detail`, `file:` URLs, wrong MIME types, a missing `;base64`
  marker, an empty payload, non-base64 payload characters, whitespace in a URL,
  a missing host, and an empty URL;
- tool calls on a user message, a tool result without an id, a non-text tool
  result, duplicate tool-call ids, and a valid tool exchange;
- oversized text parts, too many content parts, and too many messages.

`src/ai/openai.rs` adds a capability test that rejects image content without
`vision`, audio content without `audio_input`, and video content with
`AI_E_UNSUPPORTED`.
