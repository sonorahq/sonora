# Sonora Song API

The Song API exposes Sonora's current playback state to local applications, desktop widgets, websites, and other devices on your network. Use HTTP REST for one-time queries and WebSocket for live updates.

The API runs inside Sonora; no separate daemon or external service is required.

## Features and limitations

- Current track metadata: ID, title, artist, album, artwork URL, and duration.
- Playback state and current position.
- Plain and synchronized lyrics, including line and word timestamps when provided by the lyrics source.
- HTTP endpoints for playback snapshots, lyrics, listener health, and optional artwork bytes.
- WebSocket events for track changes, pause/resume, seeks, lyric changes, and position updates.
- Optional bearer-token authentication.

The API is read-only. It does not expose playback controls, provider credentials, or media streams.

## Enable and configure

1. Open **Settings → Now Playing → Song API**.
2. Set the bind address, port, and optional authentication token.
3. Press **Save** to apply the configuration.
4. Optionally enable **Share current artwork as image bytes** to let clients download the playing track's cover from `/api/v1/artwork`.
5. Turn on **Enable Song API server**.

To start the server automatically when Sonora launches, enable **Start Song API when Sonora launches**. Otherwise, the listener remains stopped until enabled manually. Saving new network settings while the server is running restarts it with the updated configuration.

### Network settings

| Setting | Description |
| --- | --- |
| Bind address | An IP address to listen on, such as **127.0.0.1**, **0.0.0.0**, or an IPv6 address. Hostnames such as **localhost** are not accepted. |
| Port | A TCP port from **1** to **65535**. The default is **8750**. |
| Authentication token | Optional shared secret required by requests when set. |
| Share current artwork as image bytes | Off by default. When enabled, `/api/v1/artwork` serves the current track's cover as image bytes. |

By default, the server listens on **127.0.0.1:8750** and is reachable only from the same computer.

Without an authentication token, requests must use a loopback **Host** and, when an **Origin** header is present, a loopback web origin such as **http://localhost:3000** or **http://127.0.0.1:3000**. Other origins and host names are refused with **403**. Responses do not include CORS permission headers, so browsers cannot read the HTTP API from another origin. Set a token before connecting from another device or exposing the listener to your network.

Use **0.0.0.0** to listen on all IPv4 network interfaces, or **::** for all IPv6 interfaces. This can make the API reachable by other devices on your network. Use a strong token, restrict access with your firewall, and only expose it on networks you trust.

The server uses plain HTTP and WebSocket (**http://** and **ws://**), not TLS. Do not expose it directly to an untrusted network or the public internet. Authentication does not encrypt traffic. Artwork sharing is off by default; when enabled, the server reads local `file://` artwork or fetches the current cover URL on demand, caches it until the source changes, and refuses images larger than 10 MiB. HTTP redirects are not followed. The listener serves at most **32** simultaneous clients, allows **10 seconds** to finish request headers, and closes clients that stop reading a response for **15 seconds**.

When the configured address is a wildcard, the URLs shown in Settings use **127.0.0.1** for **0.0.0.0**, or **[::1]** for **::**, so they work on the same computer. To connect from another device, replace that host with the computer's LAN IP address and configure an authentication token.

## HTTP REST API

All endpoints use **GET**. The playback, lyrics, and health endpoints return JSON; the artwork endpoint returns the image itself.

| Endpoint | Description |
| --- | --- |
| **GET /api/v1/current** | Complete current playback snapshot, including lyrics when available. |
| **GET /api/v1/lyrics** | Current lyrics object, or **null** when lyrics are unavailable. |
| **GET /api/v1/health** | Returns **{"ok":true}** while the listener is available. |
| **GET /api/v1/artwork** | Current track's image bytes. Available only when artwork sharing is enabled. |

### Requests

Get the current playback snapshot:

~~~sh
curl http://127.0.0.1:8750/api/v1/current
~~~

Get lyrics only:

~~~sh
curl http://127.0.0.1:8750/api/v1/lyrics
~~~

Check the listener:

~~~sh
curl http://127.0.0.1:8750/api/v1/health
~~~

Download the current track's artwork:

~~~sh
curl http://127.0.0.1:8750/api/v1/artwork --output artwork
~~~

When authentication is enabled, send the token in the **Authorization** header:

~~~sh
curl \
  -H "Authorization: Bearer YOUR_TOKEN" \
  http://127.0.0.1:8750/api/v1/current
~~~

A **token** query parameter is also accepted:

~~~text
http://127.0.0.1:8750/api/v1/current?token=YOUR_URL_ENCODED_TOKEN
~~~

Prefer the authorization header for HTTP clients. Query-string tokens can leak through logs, copied URLs, browser history, or diagnostics.

### HTTP status codes

| Status | Meaning |
| --- | --- |
| **200 OK** | The request succeeded. |
| **204 No Content** | An OPTIONS preflight request was accepted. |
| **400 Bad Request** | The WebSocket handshake is invalid. |
| **401 Unauthorized** | The configured token is missing or incorrect. |
| **403 Forbidden** | Artwork sharing is disabled. |
| **404 Not Found** | The endpoint does not exist or the current track has no artwork. |
| **405 Method Not Allowed** | The endpoint does not support the requested method. |
| **502 Bad Gateway** | The artwork could not be fetched or is not a supported image. |

When authentication is enabled, it applies to every endpoint, including artwork.

## Snapshot format

The response from **/api/v1/current** and the **data** property of every WebSocket message use the same structure:

~~~json
{
  "track": {
    "id": "provider-track-id",
    "title": "Track title",
    "artist": "Artist",
    "album": "Album",
    "artwork": "https://example.com/artwork.jpg",
    "duration_ms": 214000
  },
  "playback": {
    "state": "playing",
    "position_ms": 52300,
    "duration_ms": 214000
  },
  "lyrics": {
    "source": "lyrics-provider",
    "instrumental": false,
    "word_synced": true,
    "content": {
      "type": "synced",
      "data": {
        "lines": [
          {
            "start_ms": 51000,
            "end_ms": 54500,
            "text": "Example lyric line",
            "romanized": null,
            "words": [
              { "start_ms": 51000, "end_ms": 51800, "text": "Example" },
              { "start_ms": 51800, "end_ms": 54500, "text": "line" }
            ],
            "secondary": [],
            "voice": "lead"
          }
        ]
      }
    }
  }
}
~~~

### Field reference

| Field | Type | Description |
| --- | --- | --- |
| **track** | object or null | Current track. Null when no track is active. |
| **track.id** | string or null | Provider track ID when available. |
| **track.title** | string | Track title. |
| **track.artist** | string | Artist name or names as supplied by Sonora. |
| **track.album** | string | Album name. |
| **track.artwork** | string or null | Public HTTP(S) artwork URL when it has no query string or embedded credentials. Otherwise null; when artwork sharing is enabled, use **/api/v1/artwork** to fetch the current cover as image bytes. |
| **track.duration_ms** | integer | Track duration in milliseconds. |
| **playback.state** | string | One of **playing**, **paused**, **loading**, **stopped**, or **error**. |
| **playback.position_ms** | integer | Current playback position in milliseconds. |
| **playback.duration_ms** | integer | Playback duration in milliseconds. |
| **lyrics** | object or null | Lyrics metadata and content, or null when unavailable. |

All time values are milliseconds. Lyrics timestamps are measured from the beginning of the track. Track duration and playback duration describe the same track duration from two parts of the snapshot.

### Lyrics formats

The **lyrics.content.type** field identifies the format:

- **plain**: **data** contains **text** and optional **romanized** text. Plain lyrics have no timing information.
- **synced**: **data.lines** is an array of timed lyric lines. Each line contains **start_ms**, **end_ms**, **text**, **romanized**, **words**, **secondary**, and **voice**.

For synchronized lyrics:

- **end_ms** may be null when the end time is not known.
- **words** is an array of word objects with **start_ms**, **end_ms**, and **text**. It may be empty when word-level timing is unavailable.
- **secondary** contains alternate lyric lanes. Each lane has **start_ms**, **end_ms**, **text**, **romanized**, and **words**.
- **voice** is either **lead** or **counter**.
- **word_synced** indicates whether the available lyrics include word-level synchronization.
- **instrumental** indicates that the lyrics source marks the track as instrumental.
- **source** identifies the lyrics source.

Optional text and time fields are returned as null when unavailable. Do not assume word timestamps exist for every provider or track. Clients should fall back to line-level highlighting when **words** is empty, and to static text when the format is **plain**.

## WebSocket API

Connect to **/ws**:

~~~text
ws://127.0.0.1:8750/ws
~~~

When authentication is enabled, non-browser clients should send the bearer token in the WebSocket handshake:

~~~http
Authorization: Bearer YOUR_TOKEN
~~~

The browser WebSocket API does not allow custom handshake headers. Browser clients can instead pass the token as a URL query parameter:

~~~text
ws://127.0.0.1:8750/ws?token=YOUR_URL_ENCODED_TOKEN
~~~

Treat a URL containing a token as a secret. Do not commit it, share it, or write it to application logs.

### Message format

Every connection receives a complete initial snapshot. Each message is a JSON object with three fields:

~~~json
{
  "event": "snapshot",
  "server_time_ms": 1730000000000,
  "data": {
    "track": null,
    "playback": {
      "state": "stopped",
      "position_ms": 0,
      "duration_ms": 0
    },
    "lyrics": null
  }
}
~~~

- **event** identifies why the update was sent.
- **server_time_ms** is the server's Unix timestamp in milliseconds when the message was created.
- **data** is the latest complete playback snapshot described above.

### Events

| Event | When it is sent |
| --- | --- |
| **snapshot** | When a client first connects, reconnects, or falls behind the event stream. |
| **track_changed** | The active track changes. |
| **pause** | Playback changes to paused. |
| **resume** | Playback resumes. |
| **seek** | The playback position jumps. |
| **stop** | Playback stops or the active track is cleared. |
| **lyrics_changed** | The current lyrics change. |
| **position** | The playback position or another snapshot field changes without a more specific event. |

Every event includes the full latest snapshot, not only the changed field. Clients can therefore replace their local snapshot on every message instead of reconstructing state from partial patches.

Position updates follow Sonora's playback clock and are sent when the snapshot changes. A client may estimate the current position between messages using **server_time_ms** and **playback.state**, but should treat the next server snapshot as authoritative.

The server uses a bounded event queue. If a client cannot consume updates quickly enough, the server sends a fresh **snapshot**; intermediate events may be skipped. Buffered updates already covered by that snapshot are discarded, so a client never moves back to an older state. A reconnect also starts with a new snapshot, so clients do not need to replay missed events.

The server responds to WebSocket ping frames with pong frames. It ignores other client messages; this API is intended for receiving playback information.

## Browser client example

This example reconnects with exponential backoff and replaces its local state with each complete snapshot. Keep the token outside source control and provide it through your application's own secure configuration.

With the default tokenless configuration, serve the page from a loopback HTTP origin such as `http://localhost:3000`. Do not open it directly as a `file://` URL: browsers may send `Origin: null`, which the listener rejects.

~~~js
const endpoint = new URL("ws://127.0.0.1:8750/ws");
const token = ""; // Optional: read from your app's secure configuration.

if (token) {
  endpoint.searchParams.set("token", token);
}

let retryDelay = 500;
let manuallyClosed = false;
let socket;

function connect() {
  socket = new WebSocket(endpoint);

  socket.addEventListener("open", () => {
    retryDelay = 500;
  });

  socket.addEventListener("message", ({ data }) => {
    let message;

    try {
      message = JSON.parse(data);
    } catch {
      return;
    }

    // Every message contains a complete snapshot.
    renderPlayback({
      event: message.event,
      snapshot: message.data,
      updatedAt: message.server_time_ms,
    });
  });

  socket.addEventListener("close", () => {
    if (manuallyClosed) return;

    setTimeout(connect, retryDelay);
    retryDelay = Math.min(retryDelay * 2, 10000);
  });

  socket.addEventListener("error", () => {
    socket.close();
  });
}

function disconnect() {
  manuallyClosed = true;
  socket?.close();
}

function renderPlayback({ event, snapshot, updatedAt }) {
  // Update your widget or application UI here.
  // Position can be estimated between messages while playback is active.
  const elapsed = Math.max(0, Date.now() - updatedAt);
  const position = snapshot.playback.position_ms +
    (snapshot.playback.state === "playing" ? elapsed : 0);

  const estimatedPosition = Math.min(
    position,
    snapshot.playback.duration_ms
  );

  console.log(event, snapshot.track, estimatedPosition);
}

connect();
~~~

## Compatibility notes

- The API is local to the running Sonora instance. It is not a hosted cloud API.
- The listener must be enabled before clients can connect.
- The default bind address only accepts connections from the same machine.
- Snapshots carry a cover URL only when it is public and contains no credentials. When the user enables artwork sharing, `GET /api/v1/artwork` serves the current cover as image bytes.
- Lyrics availability and timestamp precision depend on the selected lyrics source.
- The API currently provides playback information only. Playback control endpoints are not available.
