# Spotify desktop: podcast discovery endpoints

Static read of the desktop client 1.3.12.2781, from its unpacked `xpui` bundle. The operation
names and hashes are Spotify's own.
No network requests were made. Live shapes are unverified. The field names below are the ones the JS reads.

## TL;DR

| View | Transport | Host + path | Key |
|---|---|---|---|
| Podcasts browse page (`/genre/0JQ5DArNBzkmxXHCqFLx2J`) | GraphQL persisted query | `POST https://api-partner.spotify.com/pathfinder/v2/query` | `browsePage` `f5c4e6d6…298b`, uri `spotify:page:0JQ5DArNBzkmxXHCqFLx2J` |
| "See all" of a browse shelf | GraphQL | same | `browseSection` `b13c1ccc…2d51`, uri `spotify:section:<id>` |
| Search landing grid (has the Podcasts card) | GraphQL | same | `browseAll` `dbd8b55e…9001` |
| Home with the "Podcasts" chip | GraphQL | same | `home` `5fb7da7a…9cf1`, `facet:"podcasts-chip"` |
| Podcast charts (root, categories, regions, a chart) | **spclient JSON (not GraphQL)** | `GET https://spclient.wg.spotify.com/podcast-charts-service/v2/charts/hubs` | `page_uri=spotify:podcastcharts:…` |

Only the podcast charts are served by spclient. Every browse or home shelf is pathfinder GraphQL.
`Spotify.dll` has no native browse or charts endpoint either. A string scan finds only
`hm://context-resolve/v1/autopodcast`, `hm://show-access` and `internal-podcast.spotify.net`.

## 1. Pathfinder transport (`xpui-modules.js`, host module `59429`)

- Hosts: `J8 = https://api-partner.spotify.com/pathfinder/v1` and `Cd = https://api-partner.spotify.com/pathfinder/v2`.
- The primary path uses `withHost(Cd)` (v2): `POST /query`, `Content-Type: application/json;charset=UTF-8`,
  `Accept: application/json`, `Authorization: Bearer <token>`, with no `market` param (`withoutMarket()`).
  Body:
  ```json
  {"variables": {...}, "operationName": "<name>",
   "extensions": {"persistedQuery": {"version": 1, "sha256Hash": "<hash>"}}}
  ```
- The fallback (`GraphQLFallbackUnavailableError`) goes to v1 (`J8`) and also sends `query:` text. Desktop ships no text (`null`
  4th ctor arg), so persisted hashes are the only path.
- `browseEndUserIntegration` / `homeEndUserIntegration` = `"INTEGRATION_DESKTOP"` (module `74149`,
  `fd:()=>r.De.IntegrationDesktop`, `mg:()=>r.uF.IntegrationDesktop`). Web player would be `INTEGRATION_WEB_PLAYER`.

## 2. Podcasts browse page: `browsePage`

Chunk `browse-v2.js`:
```
new q.l("browsePage","query","f5c4e6d668f5716464a231c1cc8b22c1cbf6ad68b09929fd7de813a30581298b",null)
```
Variables (paged by sections, 10 per page):
```json
{"pagePagination": {"offset": 0, "limit": 10},
 "sectionPagination": {"offset": 0, "limit": 10},
 "uri": "spotify:page:0JQ5DArNBzkmxXHCqFLx2J",
 "browseEndUserIntegration": "INTEGRATION_DESKTOP",
 "includeEpisodeContentRatingsV2": false}
```
Next page: `pagePagination.offset = data.browse.sections.pagingInfo.nextOffset`.

Page ids come from module `55578`, which holds the top chips of the browse pages:
`all: 0JQ5DArNBzkmxXHCqFLx3c`, `music: 0JQ5DAqbMKFSi39LMRT0Cy`, **`podcasts: 0JQ5DArNBzkmxXHCqFLx2J`**,
`audiobooks: 0JQ5DAqbMKFETqK4t8f1n3`, `fitness: 0JQ5DAqbMKFJ6dHNHTv6Mx`. The route `/genre/:viewId` maps to
`spotify:page:<id>` when the id matches `/^(section)?[0-9A-Za-z_-]{22}$/`, else `spotify:genre:<id>`. The id
`section<id>` maps to `spotify:section:<id>`. The old `/browse/podcasts` redirects to `/genre/podcasts-web`
(→ `spotify:genre:podcasts-web`), or to `/` when that flag is off. Prefer the `spotify:page:` id above.
Top/Trending/category shelves are not hardcoded. They are the sections this page returns.

Response shape (as read):
```
data.browse.__typename == "BrowseSectionContainer"
data.browse.header.{title.transformedLabel, subtitle.transformedLabel, color.hex, backgroundImage.sources[]}
data.browse.sections.pagingInfo.nextOffset
data.browse.sections.items[]:                      # one shelf
  uri                                              # spotify:section:<id>  (feed to browseSection)
  data.__typename: BrowseGenericSectionData | BrowseGridSectionData | BrowseRelatedSectionData |
                   BrowseSingleItemSectionData | BrowseUnsupportedSectionData
  data.title.transformedLabel, data.subtitle.transformedLabel
  targetLocation                                   # grid "see all"
  sectionItems.totalCount
  sectionItems.items[]:
    uri
    content.__typename: PodcastOrAudiobookResponseWrapper | EpisodeOrChapterResponseWrapper |
                        BrowseSectionContainerWrapper (sub-page card) | BrowseXlinkResponseWrapper | ...
    content.data.__typename: "Podcast" | "Audiobook" | "Episode" | "BrowseSectionContainer" | ...
```
Podcast card (`case"Podcast"`): `content.data.uri` (spotify:show:…), `.name`, `.publisher.name`,
`.coverArt.sources[] {url,width,height}`, `.mediaType`. Category sub-page card (`BrowseSectionContainer`):
`data.cardRepresentation.title.transformedLabel`, `.backgroundColor.hex`, `.artwork.sources[]`, and the
item `uri` (a `spotify:page:` URI fed back into `browsePage`).
`extensions.responseIds["/browse"].continuum` is only used for logging.

## 3. Shelf "See all": `browseSection`

```
new o.l("browseSection","query","b13c1cccbfcb6947753c2613411b3566485c21fd5f36d80a80bb64be61ba2d51",null)
```
```json
{"pagination": {"offset": 0, "limit": 20},
 "uri": "spotify:section:<id>",
 "browseEndUserIntegration": "INTEGRATION_DESKTOP",
 "includeEpisodeContentRatingsV2": false}
```
The response is `data.browseSection.__typename == "BrowseSection"` (or `GenericError`/`NotFound`), with `.data` and
`.sectionItems.items[]` shaped like the shelves above. Next page:
`.sectionItems.pagingInfo.nextOffset` while it is greater than 0.

## 4. Search landing: `browseAll` (`xpui-routes-search.js`)

```
new w.l("browseAll","query","dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001",null)
{"pagePagination":{"offset":0,"limit":10},"sectionPagination":{"offset":0,"limit":99},
 "browseEndUserIntegration":"INTEGRATION_DESKTOP"}
```
The response root is `data.browseStart`. You don't need it if you start from the Podcasts page id directly.

## 5. Home "Podcasts" chip: `home` (`xpui-modules.js`)

`home`, `homeSection` and `homePinnedSections` share one hash, so it is one persisted document:
`5fb7da7a03ee2776c0670856609cb85a189a3cecc36cc160b91cde79063b9cf1`.
```json
{"includeHomeChapterVideoCards": false,
 "homeEndUserIntegration": "INTEGRATION_DESKTOP",
 "timeZone": "<IANA tz>", "sp_t": "<sp_t cookie or empty>",
 "facet": "podcasts-chip",
 "sectionItemsLimit": 10,
 "includeEpisodeContentRatingsV2": false}
```
Facets (module `56798`): `"podcasts-chip"`, `"podcasts-following-chip"`, `"music-following-chip"`. Use `""` for All.
The response has `data.home.sectionContainer.sections.items[]` with `data.__typename` `Home*SectionData`. Items use the same
`content.__typename`/`content.data` wrappers (Podcast: `uri`, `name`, `publisher.name`, `coverArt.sources`).
This feed is personalised, so it is not the same as the Podcasts browse page.

## 6. Podcast charts (spclient)

Chunks `podcast-charts.js`, `podcast-charts-hub.js`, `4579.js`. Host `vH` in module `59429`:
```
https://spclient.wg.spotify.com/podcast-charts-service/v2/charts/hubs
```
All requests are `GET`, with no path suffix (`withPath` is never called) and `Accept: application/json`. They send `Authorization: Bearer`
and add `market=<session market>` automatically, since `withoutMarket` is not called. `withEndpointIdentifier` is a metrics label, not a path.

| Call (endpoint id) | Query params |
|---|---|
| `/podcast-charts-hubs/regions` | `page_uri=spotify:podcastcharts:regions` |
| `/podcast-charts-hubs/root` | `page_uri=spotify:podcastcharts:region:<cc>` |
| `/podcast-charts-hubs/categories` | `page_uri=spotify:podcastcharts:categories:<cc>` (only when root lists one) |
| `/podcast-charts-hubs/{chartType}` | `page_uri=<chart uri>&usePodcastV3Charts=true` |

Chart URI: `spotify:podcastcharts:chart:top:<cc>` and `spotify:podcastcharts:chart:trending:<cc>`. A category is
`spotify:podcastcharts:chart:category:<cc>:<categoryId>`. `<cc>` is lowercase. The client accepts only these markets:
`us ar au at br ca cl co dk fi fr de in id ie it jp mx nz no ph pl es se nl gb`, and falls back to `us`.

Response is a hubs-style JSON. The fields read are:
- chart: `header.text.title`, `header.text.subtitle`, `header.images.main.uri`, `header.custom.color`.
  `body[]` row: `metadata.uri` (kept only if it starts with `spotify:show:`), `text.title` (show name),
  `text.subtitle` (publisher), `text.description`, `images.main.uri` (cover), `custom.rankIcon`
  (`UP`/`DOWN`/`UNCHANGED`). The rank is the array index + 1.
- root: `body[]` with `metadata.uri ?? events.click.data.uri`, `text.title`, `images.main.uri`. The URIs match
  `^spotify:podcastcharts:chart:top:[^:]+$`, `…:trending:[^:]+$`, or `^spotify:podcastcharts:categories:[^:]+$`
  (which only flags `hasCategoryHub`).
- categories: `body[]` `metadata.uri` matches `^spotify:podcastcharts:chart:category:[^:]+:([^:]+)$`
  (group 1 = categoryId), plus `text.title` and `images.main.uri`.
- regions: `body[]` `metadata.uri` matches `^spotify:podcastcharts:region:([a-z]{2})$`, plus `text.title` (the country name).

Routes: `/podcastcharts` (hub) and `/podcastcharts/:chartType/:marketCode`. The legacy `/genre/0JQ5DAB3zgCauRwnvdEQjJ`
redirects to `/podcastcharts`.

## Notes for Sonora

- Charts are the only discovery source that fits the "spclient only" preference. They are plain JSON, Bearer-auth, and add
  `client-token` the same way other spclient calls do. The rows already carry uri/name/publisher/cover, and extended-metadata
  SHOW_V4 can enrich them.
- Browse shelves (Top podcasts, Trending, categories) exist only as pathfinder v2 persisted queries. Pathfinder
  is not the public Web API (`api.spotify.com`), but it is a different host, and its hashes rotate with client releases.
  A hash is rejected with `PersistedQueryNotFound` and needs re-extracting.
- Seen hardcoded but not podcast-specific: home section `spotify:section:0JQ5DAnM3wGh0gz1MXnu8o` = `TrendingEpisodes`.
