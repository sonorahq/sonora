// A Cloudflare Worker that lets Sonora translate lyrics through Gemini in places
// where Gemini is not reachable directly. It speaks the OpenAI chat completions
// shape on its front door and calls Gemini on its back door, so in Sonora you
// pick the OpenAI-compatible service and paste this Worker's address as the
// server address, with the model name below.
//
// Your Gemini API key lives only as a Worker secret: never paste it into this
// file. The relay key is a password of your own choosing that keeps strangers
// from spending your Gemini quota: Sonora sends it as the API key, and the
// Worker checks it matches the secret before calling Gemini.
//
// Set both secrets before deploying:
//   npx wrangler secret put GEMINI_API_KEY
//   npx wrangler secret put RELAY_KEY

const MODEL = "gemini-3.5-flash-lite";

// Gemini's finish reason in the OpenAI shape Sonora reads: a cut-short answer
// must reach the app as "length" so it is refused instead of cached, and a
// blocked one as "content_filter".
export function finishReason(data) {
  if (data?.promptFeedback?.blockReason) return "content_filter";
  const reason = data?.candidates?.[0]?.finishReason;
  if (reason === "MAX_TOKENS") return "length";
  if (reason === "SAFETY" || reason === "RECITATION" || reason === "BLOCKLIST" || reason === "PROHIBITED_CONTENT") {
    return "content_filter";
  }
  return "stop";
}


// Whether the asked-for key is the relay key, compared in time that does
// not depend on how much of it matches, so a stranger cannot learn the key
// a character at a time from how long the refusal takes.
export function keyMatches(asked, expected) {
  const encoder = new TextEncoder();
  const a = encoder.encode(asked ?? "");
  const b = encoder.encode(`Bearer ${expected}`);
  let difference = a.length ^ b.length;
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    difference |= (a[i] ?? 0) ^ (b[i] ?? 0);
  }
  return difference === 0;
}

export default {
  async fetch(request, env) {
    if (request.method !== "POST") {
      return new Response("Method not allowed", { status: 405 });
    }
    const url = new URL(request.url);
    if (!url.pathname.endsWith("/chat/completions")) {
      return new Response("Not found", { status: 404 });
    }
    // Without both secrets the relay stays shut: an open relay would let
    // anyone spend the owner's Gemini quota.
    if (!env.RELAY_KEY || !env.GEMINI_API_KEY) {
      return new Response("Relay is not configured", { status: 500 });
    }
    const asked = request.headers.get("Authorization");
    if (!keyMatches(asked, env.RELAY_KEY)) {
      return new Response("Unauthorized", { status: 401 });
    }
    let body;
    try {
      // The cap is on bytes, not characters: a Persian or Japanese sheet
      // is up to three bytes a character, so counting characters would let
      // a request several times the cap through.
      const raw = await request.arrayBuffer();
      if (raw.byteLength > 256 * 1024) {
        return new Response("Request too large", { status: 413 });
      }
      body = JSON.parse(new TextDecoder().decode(raw));
    } catch {
      return new Response("Bad request", { status: 400 });
    }
    const messages = Array.isArray(body.messages) ? body.messages : [];
    const prompt = messages
      .map((message) => message.content ?? "")
      .filter(Boolean)
      .join("\n\n");
    if (!prompt) {
      return new Response("Bad request", { status: 400 });
    }
    const gemini = await fetch(
      `https://generativelanguage.googleapis.com/v1beta/models/${MODEL}:generateContent`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "x-goog-api-key": env.GEMINI_API_KEY,
        },
        body: JSON.stringify({
          contents: [{ parts: [{ text: prompt }] }],
          generationConfig: { temperature: 0 },
        }),
      },
    );
    if (!gemini.ok) {
      console.error(`Gemini answered ${gemini.status}`);
      const headers = {};
      const retryAfter = gemini.headers.get("Retry-After");
      if (retryAfter) headers["Retry-After"] = retryAfter;
      return new Response("Gemini request failed", { status: gemini.status, headers });
    }
    const data = await gemini.json();
    const text = (data.candidates ?? [])
      .flatMap((candidate) => candidate.content?.parts ?? [])
      .map((part) => part.text ?? "")
      .join("");
    return Response.json({
      choices: [{ message: { role: "assistant", content: text }, finish_reason: finishReason(data) }],
    });
  },
};
