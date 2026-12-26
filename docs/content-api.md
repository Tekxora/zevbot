# Content API

ZevBot can write, schedule and publish articles on your own website. The website offers this small API, and you connect it in **Settings → Websites** with its address and a token. ZevBot keeps the token on the server: the model and the browser never see it.

Any stack works. Put the endpoints below behind one https address, for example `https://shop.example/api/content/v1`.

## Rules

- Every request carries `Authorization: Bearer <token>`. Store only a hash of the token on your site.
- Bodies and answers are JSON, except the image upload.
- An error is a non-2xx status with `{"error": "what went wrong"}`. ZevBot shows that text.

## Endpoints

| Request | What it does | Answer |
| --- | --- | --- |
| `GET /posts?page=1` | Lists posts of every status, without bodies | `{"posts": [...], "pagination": {"totalPages": 3}}` |
| `GET /posts?q=words` | Searches posts | `{"posts": [...]}` |
| `GET /posts/{id}` | One post with its `html` | `{"post": {...}}` |
| `POST /posts` | Creates a post | `{"post": {...}}` |
| `PUT /posts/{id}` | Changes only the fields sent | `{"post": {...}}` |
| `POST /media?name=seo-name&alt=text` | Uploads one image as multipart, field `file` | `{"url": "https://..."}` |

Post ids may hold letters, digits, `-` and `_`, up to 64 characters.

## A post

```json
{
  "id": "abc123",
  "title": "How to choose running shoes",
  "slug": "how-to-choose-running-shoes",
  "excerpt": "Short summary",
  "metaTitle": "Search title",
  "metaDescription": "Search description",
  "focusKeyword": "running shoes",
  "featuredImage": "https://shop.example/media/shoes.webp",
  "featuredAlt": "Runner tying a shoe",
  "category": "Guides",
  "tags": ["running", "shoes"],
  "author": "Shop Team",
  "html": "<p>...</p>",
  "published": true
}
```

In answers, add `status`, `url` (the public address), `publishedAt` and `scheduledAt` when they apply.

`published: true` publishes now; `false` keeps a draft.

## Scheduling

Leave **The website schedules posts itself** off if your site only knows drafts and published posts. ZevBot then keeps the schedule and publishes at the right time.

Turn it on if your site also accepts these fields. The website publishes by itself, even while ZevBot is offline.

- `status`: `draft`, `scheduled` or `published`
- `scheduledAt`: ISO time with zone, such as `2026-01-15T09:00:00+00:00`

## The file behind it

Settings writes `DATA_DIR/content-sites.json`. Only `api` and `token` are required.

```json
{
  "shop": {
    "api": "https://shop.example/api/content/v1",
    "token": "<token>",
    "name": "Shop",
    "domain": "shop.example",
    "author": "Shop Team",
    "color": "#4f7cff",
    "scheduling": false
  }
}
```
