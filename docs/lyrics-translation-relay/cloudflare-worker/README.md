# Cloudflare Worker relay

A Worker that relays Sonora's lyric translations to Gemini. Nothing to host
yourself; Cloudflare runs it.

## What you need

- A Cloudflare account.
- A Gemini API key, from [Google AI Studio](https://aistudio.google.com/).
  Keep it secret: it is only ever typed into the secret command below, never
  into a file.
- A relay key of your own choosing — any random string, for example one from a
  password generator. It keeps strangers from spending your Gemini quota.

## Set it up

1. Install Wrangler if you have not already: `npm install -g wrangler`.
2. From this folder, set the two secrets:
   ```
   npx wrangler secret put GEMINI_API_KEY
   npx wrangler secret put RELAY_KEY
   ```
   Each command asks you to paste the value once. Nothing is written to disk.
3. Deploy:
   ```
   npx wrangler deploy
   ```
   Wrangler prints the Worker's address, ending in `.workers.dev`.
4. In Sonora, go to Settings → Lyrics → Translation and set:
   - Service: **OpenAI-compatible**
   - Server address: the Worker's address from step 3
   - Model: `gemini-3.5-flash-lite`
   - API key: the relay key you chose in step 2 — then press **Save**.

The model name is fixed on the relay itself, so it cannot be spent on a
costlier model: whatever model name Sonora sends, the relay always asks
`gemini-3.5-flash-lite`. Type that name in Sonora so the settings say what
actually answers; another name is ignored, not an error.

## Check it works

Play a song whose lyrics are not in your chosen language. The translation
appears under each line. If it does not, check the Worker's logs with
`npx wrangler tail` while a song plays: a `401` means the relay key in Sonora
does not match the secret. A `Gemini answered …` line names only Gemini's
status code; the relay never logs lyrics or keys.

## Costs

Cloudflare's free tier covers a Worker's usual translation traffic. Gemini's
own free tier covers the model named above at its usual limits; beyond those,
Gemini bills the Google Cloud project the key belongs to.
