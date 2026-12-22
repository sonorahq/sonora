# Lyrics translation relay

Sonora can translate lyrics through Gemini, but in some places Gemini itself is
not reachable directly. A relay sits in between: Sonora talks to the relay, and
the relay talks to Gemini.

You only need a relay when you pick Gemini or an OpenAI-compatible service and
it cannot be reached from where you are. The free Google Translate service
needs no relay and no key.

## The two relays

- [`cloudflare-worker/`](cloudflare-worker/) — a Cloudflare Worker. Nothing to
  host yourself; Cloudflare runs it.
- [`own-server/`](own-server/) — a small script you run on your own server.

Both speak the same shape on their front door: the OpenAI chat completions
shape, so in Sonora you pick the **OpenAI-compatible** service and paste the
relay's address as the server address. Both call Gemini on their back door with
a key only the relay holds. Pick one; you never need both.

## Settings in Sonora

Once a relay is up, in Settings → Lyrics → Translation:

- Service: **OpenAI-compatible**
- Server address: the relay's address (see the relay's own README)
- Model: `gemini-3.5-flash-lite`
- API key: the relay key you chose when you set the relay up (see its README).
  Sonora needs a key saved before it tries; the relay checks it matches the one
  you chose, and uses its own Gemini key for the actual request.

The model name is fixed on the relay itself, so it cannot be spent on a
costlier model: whatever model name Sonora sends, the relay always asks
`gemini-3.5-flash-lite`. Type that name in Sonora so the settings say what
actually answers; another name is ignored, not an error.

## Privacy

A relay sees the lyrics it translates — that is what it is for — and nothing
else. It keeps no copy: each request is translated and answered on the spot.
Your Gemini API key lives only as a secret on the relay itself. Never paste a
real key, address, or password into any file in this folder: the examples here
use placeholders such as `YOUR_GEMINI_API_KEY` and `YOUR_RELAY_URL`.
