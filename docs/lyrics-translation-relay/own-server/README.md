# Own-server relay

A small script that relays Sonora's lyric translations to Gemini, running on a
server of your own. It needs Node 18 or later and nothing else to install.

## What you need

- A server that can reach Gemini, with Node 18 or later.
- A Gemini API key, from [Google AI Studio](https://aistudio.google.com/).
  Keep it secret: it is only ever typed into the command below, never into a
  file.
- A relay key of your own choosing — any random string, for example one from a
  password generator. It keeps strangers from spending your Gemini quota.

## Set it up

1. Copy `server.mjs` onto the server.
2. Start it, with your own values in place of the placeholders:
   ```
   GEMINI_API_KEY=YOUR_GEMINI_API_KEY RELAY_KEY=YOUR_RELAY_KEY node server.mjs
   ```
   It listens on port 8080 on this machine. Pass `PORT=YOUR_PORT` in front to
   listen elsewhere. For a server that stays up, run it under your system's
   service manager (for example systemd) instead of in a terminal that closes.
3. Put an HTTPS reverse proxy in front of it (for example Caddy or nginx with
   a certificate for your domain) forwarding to `http://localhost:8080`.
   Sonora refuses a plain-HTTP address on another machine, because the relay
   key and the lyrics would cross the network in the clear; the proxy is what
   gives the relay its `https://` address.
4. In Sonora, go to Settings → Lyrics → Translation and set:
   - Service: **OpenAI-compatible**
   - Server address: the proxy's address, for example `https://YOUR_SERVER`
   - Model: `gemini-3.5-flash-lite`
   - API key: the relay key you chose in step 2 — then press **Save**.

The model name is fixed on the relay itself, so it cannot be spent on a
costlier model: whatever model name Sonora sends, the relay always asks
`gemini-3.5-flash-lite`. Type that name in Sonora so the settings say what
actually answers; another name is ignored, not an error.

## Check it works

Play a song whose lyrics are not in your chosen language. The translation
appears under each line. If it does not, watch the server's output while a
song plays: a `401` means the relay key in Sonora does not match the one the
server started with. A `Gemini answered …` line names only Gemini's status
code; the relay never logs lyrics or keys.

## Costs

Gemini's free tier covers the model named above at its usual limits; beyond
those, Gemini bills the Google Cloud project the key belongs to.
