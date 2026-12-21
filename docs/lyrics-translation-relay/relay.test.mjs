// Run with: node --test docs/lyrics-translation-relay/relay.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import worker, { finishReason as workerFinish } from "./cloudflare-worker/worker.js";
import { finishReason as serverFinish } from "./own-server/server.mjs";

for (const finishReason of [workerFinish, serverFinish]) {
  test("a cut-short Gemini answer reads as length", () => {
    assert.equal(finishReason({ candidates: [{ finishReason: "MAX_TOKENS" }] }), "length");
  });
  test("a blocked Gemini answer reads as content_filter", () => {
    assert.equal(finishReason({ promptFeedback: { blockReason: "SAFETY" } }), "content_filter");
    assert.equal(finishReason({ candidates: [{ finishReason: "SAFETY" }] }), "content_filter");
  });
  test("a finished Gemini answer reads as stop", () => {
    assert.equal(finishReason({ candidates: [{ finishReason: "STOP" }] }), "stop");
    assert.equal(finishReason({}), "stop");
  });
}

const env = { RELAY_KEY: "relay", GEMINI_API_KEY: "gemini" };
function ask() {
  return new Request("https://relay.example/v1/chat/completions", {
    method: "POST",
    headers: { Authorization: "Bearer relay", "Content-Type": "application/json" },
    body: JSON.stringify({ messages: [{ role: "user", content: "hello" }] }),
  });
}

test("the worker passes Retry-After through on a rate limit", async () => {
  const realFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    new Response("slow down", { status: 429, headers: { "Retry-After": "120" } });
  try {
    const answer = await worker.fetch(ask(), env);
    assert.equal(answer.status, 429);
    assert.equal(answer.headers.get("Retry-After"), "120");
  } finally {
    globalThis.fetch = realFetch;
  }
});

test("the worker passes finish_reason through", async () => {
  const realFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    Response.json({
      candidates: [
        { finishReason: "MAX_TOKENS", content: { parts: [{ text: "Bonjour le mon" }] } },
      ],
    });
  try {
    const answer = await worker.fetch(ask(), env);
    const body = await answer.json();
    assert.equal(body.choices[0].finish_reason, "length");
  } finally {
    globalThis.fetch = realFetch;
  }
});

test("the worker stays shut without both secrets", async () => {
  const answer = await worker.fetch(ask(), {});
  assert.equal(answer.status, 500);
});
