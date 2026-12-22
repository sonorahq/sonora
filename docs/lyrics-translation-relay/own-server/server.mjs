// A small relay that lets Sonora translate lyrics through Gemini in places
// where Gemini is not reachable directly. It speaks the OpenAI chat completions
// shape on its front door and calls Gemini on its back door, so in Sonora you
// pick the OpenAI-compatible service and paste this server's address as the
// server address, with the model name below.
//
// Run it with Node 18 or later (no dependencies to install):
//   GEMINI_API_KEY=YOUR_GEMINI_API_KEY RELAY_KEY=YOUR_RELAY_KEY node server.mjs
//
// Your Gemini API key lives only in the environment: never paste it into this
// file. The relay key is a password of your own choosing that keeps strangers
// from spending your Gemini quota: Sonora sends it as the API key, and the
// server checks it matches before calling Gemini. Set RELAY_KEY to the same
// string you save as the API key in Sonora. Both keys are required: without
// RELAY_KEY the relay refuses to start, so it can never run open. It listens
// on localhost only; put a reverse proxy with HTTPS in front of it.

import http from "node:http";
import { createHash, timingSafeEqual } from "node:crypto";

const PORT = Number(process.env.PORT ?? 8080);
const MODEL = "gemini-3.5-flash-lite";
const GEMINI_API_KEY = process.env.GEMINI_API_KEY;
const RELAY_KEY = process.env.RELAY_KEY;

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
// a character at a time from how long the refusal takes. Both sides are
// hashed first, so the comparison always runs over the same length.
export function keyMatches(asked, expected) {
  const digest = (value) => createHash("sha256").update(value ?? "").digest();
  return timingSafeEqual(digest(asked), digest(`Bearer ${expected}`));
}

const runDirectly =
  process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href;
if (runDirectly && (!GEMINI_API_KEY || !RELAY_KEY)) {
  console.error("Set GEMINI_API_KEY and RELAY_KEY first.");
  process.exit(1);
}

const server = http.createServer((request, response) => {
  handle(request, response).catch(() => {
    // A failed Gemini call answers 502 and the relay stays up for the next
    // song; nothing about the request is logged.
    if (!response.headersSent) {
      response.writeHead(502, { "Content-Type": "application/json" });
    }
    response.end(JSON.stringify({ error: "relay failed" }));
  });
});

async function handle(request, response) {
  if (request.method !== "POST" || !request.url.endsWith("/chat/completions")) {
    response.writeHead(404).end("Not found");
    return;
  }
  if (!keyMatches(request.headers.authorization, RELAY_KEY)) {
    response.writeHead(401).end("Unauthorized");
    return;
  }
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > 256 * 1024) {
      response.writeHead(413).end("Request too large");
      return;
    }
    chunks.push(chunk);
  }
  let body;
  try {
    body = JSON.parse(Buffer.concat(chunks).toString("utf-8"));
  } catch {
    response.writeHead(400).end("Bad request");
    return;
  }
  const messages = Array.isArray(body.messages) ? body.messages : [];
  const prompt = messages
    .map((message) => message.content ?? "")
    .filter(Boolean)
    .join("\n\n");
  if (!prompt) {
    response.writeHead(400).end("Bad request");
    return;
  }
  const gemini = await fetch(
    `https://generativelanguage.googleapis.com/v1beta/models/${MODEL}:generateContent`,
    {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-goog-api-key": GEMINI_API_KEY,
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
    response.writeHead(gemini.status, headers).end("Gemini request failed");
    return;
  }
  const data = await gemini.json();
  const text = (data.candidates ?? [])
    .flatMap((candidate) => candidate.content?.parts ?? [])
    .map((part) => part.text ?? "")
    .join("");
  response.writeHead(200, { "Content-Type": "application/json" });
  response.end(
    JSON.stringify({
      choices: [{ message: { role: "assistant", content: text }, finish_reason: finishReason(data) }],
    }),
  );
}

if (runDirectly) {
  server.listen(PORT, "127.0.0.1", () => {
    console.log(`Lyrics relay listening on http://localhost:${PORT}`);
  });
}
